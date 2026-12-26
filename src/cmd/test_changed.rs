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
//! Rust (T-205): the selected targets of each project are built once,
//! untraced ([`RustBuild::build`]); each unit then runs its test executable
//! directly under the tracer. A compiled test binary reads no source files,
//! so the files its dep-info lists (with its executable and the manifests,
//! [`RustBuild::unit_inputs`]) are added to its trace as read. A failed build
//! fails every selected unit of its package; doc tests run untraced.
//!
//! First run (DEC-054): a unit without a pass record that did not fail runs
//! only when one of its static inputs changed since the base (the cycle's
//! start commit, else the merge-base with the target branch); otherwise it is
//! skipped without a record ([`no_history_base`]).
//!
//! Without a tracer (`tracer = "off"`, or the check fails) every unit runs,
//! untraced as before, with the warning `warning: no tracer (<reason>):
//! every unit runs`; there is no static-only guess.
//!
//! - `--dry-run` prints the selection and runs nothing.
//! - `--explain <path>...` prints every unit that has the path among its
//!   inputs and why: for a unit with a traced pass what it observed (`read
//!   it`, `listed its folder`, `looked for it while it was missing`,
//!   `compiled it`, `wrote it`) and `static import` from the graph, else the
//!   static input. It then lists the units that always run (`untraceable:
//!   <reason>`, `no traced pass yet`). It runs nothing either.
//! - `--all` selects every unit.
//! - `--audit` (T-208) computes the selection, then runs every unit traced and
//!   records the results as a normal run. Each unit that failed although the
//!   selection would have skipped it is printed as `MISSED <unit>`; each
//!   failing selected unit is printed as `failed <unit>  (it was selected)`.
//!   Any failing unit makes the exit code 1. With no missed unit the audit
//!   also prints `audit: no failing unit was outside the selection (<n>
//!   selected, <m> skipped)`.
//!

//! Phase rule: running tests is refused in `CODE`; `--dry-run` and
//! `--explain` are allowed in every phase. With no cycle running (`OFF` or
//! `DONE`) everything is allowed.
//!
//! The exit code is 1 when any unit failed and 0 otherwise. The report of a
//! failed run is still printed (see [`Report::with_failure`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Condvar, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::accepted;
use crate::cli::TestChangedArgs;
use crate::cmd::run::take_turn;
use crate::cmd::{Ctx, Report};
use crate::config::{self, CompiledConfig, PhaseConfig, TracerMode};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::queue::Target;
use crate::runner::{self, Echo, RunOptions, RunOutcome};
use crate::select::engine::{
    NoHistoryBase, TraceContext, select_since, select_traced_since, traced_inputs,
};
use crate::select::rust_run::{RustBuild, UnitInputs, format_step_line};
use crate::select::store::{
    PassRecord, PassStore, STORE_DIR, TracedPass, TracedPassInput, timestamp_now,
};
use crate::select::trace::{
    self, DigestContext, Normalizer, Observation, TraceLog, TraceRoots, Tracer,
};
use crate::select::{
    self, Choice, Deps, FileUniverse, Project, Reason, Selection, Stack, StackEntry, StackRunner,
    TestUnit, UnitCommand, UnitResult, default_ignore, digest, in_dir, is_ignored,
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

/// Untraceable reason recorded when a unit fails alone under the tracer but
/// passes when run without the tracer (M25, T-216, DEC-045).
pub const TRACER_ONLY_FAILURE_REASON: &str = "fails only under the tracer";

/// How often the pass store is saved at most while traced units finish; it is
/// always saved at the end.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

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
    let (mut state, mut config) = load()?;
    // Only a run that starts tests queues (DEC-068). A refused run never waits;
    // after the wait everything is read again, because it may have changed.
    let turn = if runs_tests {
        let turn = take_turn(ctx, &repo, &store, Target::TestChanged, args.no_wait)?;
        (state, config) = load()?;
        Some(turn)
    } else {
        None
    };
    let tracing = Tracing::decide(&config, tracers);
    let no_history = if args.all {
        None
    } else {
        no_history_base(&repo, &state, &config)
    };
    let plan = Plan::build(&repo, &config, args.all, tracing, no_history)?;

    if explaining {
        return Ok(explain_report(&plan, &args.explain));
    }
    if args.dry_run {
        return Ok(dry_run_report(&plan, args.all));
    }
    let mut report = if args.audit {
        run_audit(&repo, ctx, plan, tracers, untraced, config.test_jobs())?
    } else {
        run_selected(
            &repo,
            ctx,
            &plan,
            args.all,
            tracers,
            untraced,
            config.test_jobs(),
        )?
    };
    if let Some(turn) = &turn {
        report.data["waited_ms"] = json!(turn.waited_ms);
    }
    Ok(report)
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

/// Everything the selection needs and produced.
struct Plan {
    universe: FileUniverse,
    entries: Vec<select::StackEntry>,
    /// The discovered projects, in registry order.
    projects: Vec<Project>,
    /// For every project the index of its stack in `entries`.
    owners: Vec<usize>,
    ignore: Vec<String>,
    /// The owner's `[test_select] ignore` entries, without the built-in list.
    user_ignore: Vec<String>,
    /// The owner's `[test_select] global` entries.
    user_global: Vec<String>,
    /// The `[test_select] rust_args` of every cargo call.
    rust_args: Vec<String>,
    store: PassStore,
    selection: Selection,
    tracing: Tracing,
    /// The environment digest of this run, recorded with every traced pass.
    env: String,
    /// The base that judged the units without pass history, if any (DEC-054).
    no_history: Option<NoHistoryBase>,
}

impl Plan {
    fn build(
        repo: &Repo,
        config: &CompiledConfig,
        all: bool,
        tracing: Tracing,
        no_history: Option<NoHistoryBase>,
    ) -> Result<Self, PhaseError> {
        let root = repo.root();
        let universe = FileUniverse::from_git(root)?;
        let entries = select::registry(config);

        let mut projects = Vec::new();
        let mut owners = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            for project in entry.graph.discover(&universe, root)? {
                projects.push(project);
                owners.push(index);
            }
        }
        drop_ignored_projects(&mut projects, &mut owners, config.test_select_ignore());
        add_global_files(&mut projects, &universe, config.test_select_global());

        let mut ignore = default_ignore(config.clean_ignore());
        ignore.extend(config.test_select_ignore().iter().cloned());

        let store = PassStore::load(&repo.phase_dir())?;
        let env = trace::current_env_digest();
        let selection = match &tracing {
            Tracing::On => {
                let mut selection = select_traced_since(
                    &projects,
                    &universe,
                    &ignore,
                    config.test_select_separate(),
                    &store,
                    all,
                    TraceContext::new(root, &env),
                    config.test_select_ignore(),
                    config.test_select_global(),
                    no_history.as_ref(),
                )?;
                run_untraced_passes(&mut selection, &store);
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
        Ok(Self {
            universe,
            entries,
            projects,
            owners,
            ignore,
            user_ignore: config.test_select_ignore().to_vec(),
            user_global: config.test_select_global().to_vec(),
            rust_args: config.rust_args().to_vec(),
            store,
            selection,
            tracing,
            env,
            no_history,
        })
    }

    fn unit_count(&self) -> usize {
        self.selection.selected.len() + self.selection.skipped.len()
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
            !matches!(choice.reason, Reason::NoHistoryUnchanged { .. })
                && store
                    .get(&choice.id)
                    .is_none_or(|record| record.trace.is_none())
        },
        &Reason::Untraceable(NOT_TRACED_REASON.to_string()),
    );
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
/// is discovered (DEC-053). A project in the repository root is never dropped.
fn drop_ignored_projects(projects: &mut Vec<Project>, owners: &mut Vec<usize>, ignore: &[String]) {
    if ignore.is_empty() {
        return;
    }
    let mut kept = Vec::with_capacity(projects.len());
    let mut kept_owners = Vec::with_capacity(owners.len());
    for (project, owner) in projects.drain(..).zip(owners.drain(..)) {
        if !project.dir.is_empty() && is_ignored(&project.dir, ignore) {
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

fn dry_run_report(plan: &Plan, all: bool) -> Report {
    let mut human = selection_text(&plan.selection, plan.unit_count());
    if let Some(line) = no_history_line(plan) {
        human.push('\n');
        human.push_str(&line);
    }
    if let Some(warning) = plan.tracing.warning() {
        human = format!("{warning}\n{human}");
    }
    let data = json!({
        "dry_run": true,
        "all": all,
        "no_history": no_history_json(plan),
        "traced": plan.tracing.traced(),
        "warning": plan.tracing.warning(),
        "units": plan.unit_count(),
        "selected": choices_json(&plan.selection.selected),
        "skipped": choices_json(&plan.selection.skipped),
        "results": [],
    });
    Report::new(COMMAND, data, human).with_next(vec!["phase test-changed".to_string()])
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

/// The selected units with their reasons and the count of skipped ones.
fn selection_text(selection: &Selection, total: usize) -> String {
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
    for choice in &selection.selected {
        text.push_str(&format!("\n  run {}  ({})", choice.id, choice.reason));
    }
    text
}

fn choices_json(choices: &[Choice]) -> Value {
    Value::Array(
        choices
            .iter()
            .map(|choice| {
                json!({
                    "id": choice.id,
                    "stack": choice.stack,
                    "project": choice.project_dir,
                    "reason": choice.reason.to_string(),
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
        if hits.is_empty() {
            human.push(format!("  {}", no_unit_note(plan, &path)));
        }
        for hit in &hits {
            human.push(format!("  {}: {} ({})", hit.id, hit.why, hit.decision));
        }
        entries.push(json!({
            "path": path,
            "in_repository": plan.universe.contains(&path),
            "ignored": is_ignored(&path, &plan.ignore),
            "units": hits.iter().map(|hit| json!({
                "id": hit.id,
                "why": hit.why,
                "how": hit.how,
                "selected": hit.selected,
                "reason": hit.reason,
            })).collect::<Vec<_>>(),
        }));
    }
    let always = always_running_units(plan);
    if !always.is_empty() {
        human.push("Units that always run:".to_string());
        for (id, why) in &always {
            human.push(format!("  {id}: {why}"));
        }
    }
    let data = json!({
        "explain": entries,
        "always_run": always
            .iter()
            .map(|(id, why)| json!({ "id": id, "why": why }))
            .collect::<Vec<_>>(),
    });
    Report::new(COMMAND, data, human.join("\n"))
        .with_next(vec!["phase test-changed --dry-run".to_string()])
}

/// One unit that has the explained path among its inputs.
struct Hit {
    id: String,
    /// What the unit did with the path, in words.
    why: String,
    /// The same as one word per fact: `read`, `compiled`, `listed`,
    /// `listed-folder`, `absent`, `written`, `static-import`, `input`.
    how: Vec<&'static str>,
    selected: bool,
    reason: String,
    decision: String,
}

fn explaining_units(plan: &Plan, path: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for project in &plan.projects {
        for unit in &project.units {
            let Some(choice) = plan.selection.get(&unit.id) else {
                continue;
            };
            let facts = match traced_pass_of(plan, &unit.id) {
                Some(traced) => observed_facts(unit, traced, path),
                None if choice.inputs.contains_key(path) => {
                    vec![(input_kind(project, unit, path), "input")]
                }
                None => Vec::new(),
            };
            if facts.is_empty() {
                continue;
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
                why: facts
                    .iter()
                    .map(|(words, _)| *words)
                    .collect::<Vec<_>>()
                    .join(", "),
                how: facts.iter().map(|(_, how)| *how).collect(),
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

/// What the unit's last traced pass did with `path` (words and one-word
/// kind), in a fixed order: the observations, then the static import.
fn observed_facts(
    unit: &TestUnit,
    traced: &TracedPass,
    path: &str,
) -> Vec<(&'static str, &'static str)> {
    let static_import = matches!(&unit.deps, Deps::Files(files) if files.contains(path));
    let rust = unit.stack == crate::select::Stack::Rust;
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut facts = Vec::new();
    let mut seen = BTreeSet::new();
    for observation in traced.observations.keys() {
        let fact = match observation {
            // The compiler read a source of a Rust test binary: its
            // dep-info lists it, the program never opens it.
            Observation::Read(p) if p == path && rust && static_import => {
                ("compiled it", "compiled")
            }
            Observation::Read(p) if p == path => ("read it", "read"),
            Observation::Listed(p) if p == path => ("listed it", "listed"),
            Observation::Listed(p) if p == folder && !path.is_empty() => {
                ("listed its folder", "listed-folder")
            }
            Observation::Absent(p) if p == path => ("looked for it while it was missing", "absent"),
            Observation::Written(p) if p == path => ("wrote it", "written"),
            _ => continue,
        };
        if seen.insert(fact.1) {
            facts.push(fact);
        }
    }
    if static_import {
        facts.push(("static import", "static-import"));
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
    if !plan.universe.contains(path) {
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
    plan: &Plan,
    all: bool,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    jobs: usize,
) -> Result<Report, PhaseError> {
    let selection = &plan.selection;

    if let Some(warning) = plan.tracing.warning() {
        warn_line(ctx, &warning);
    }
    echo_line(ctx, &selection_text(selection, plan.unit_count()));
    for choice in &selection.skipped {
        echo_line(ctx, &step_line(&choice.id, "skipped", 0.0));
    }

    let (results, warnings) = execute(repo, ctx, plan, tracers, untraced, jobs)?;
    Ok(run_report(plan, all, &results, &warnings))
}

/// Runs the selected units of `plan` (traced when the tracer works), records
/// every result in the pass store and returns the results and the warnings
/// of the retry ladder.
fn execute(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    jobs: usize,
) -> Result<(Vec<UnitResult>, Vec<String>), PhaseError> {
    let mut recorder = Recorder::new(repo, plan);
    let outcome = if plan.tracing.traced() {
        run_traced(repo, ctx, plan, tracers, untraced, jobs, &mut recorder)
    } else {
        run_untraced(repo, ctx, plan, &mut recorder)
    };
    if let Err(error) = outcome {
        // Keep the passes recorded so far; the original error is the one to report.
        let _ = recorder.store.save();
        return Err(error);
    }
    recorder.store.save()?;
    Ok((recorder.results, recorder.warnings))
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
    let chosen = plan.selection.clone();
    if let Some(warning) = plan.tracing.warning() {
        warn_line(ctx, &warning);
    }
    echo_line(ctx, &selection_text(&chosen, plan.unit_count()));
    echo_line(
        ctx,
        &format!("audit: running all {} test units", plan.unit_count()),
    );
    select_skipped(&mut plan.selection, |_| true, &Reason::All);

    let (results, warnings) = execute(repo, ctx, &plan, tracers, untraced, jobs)?;
    Ok(audit_report(&plan, &chosen, &results, &warnings))
}

fn audit_report(
    plan: &Plan,
    chosen: &Selection,
    results: &[UnitResult],
    warnings: &[String],
) -> Report {
    let skipped: BTreeSet<&str> = chosen.skipped_ids().into_iter().collect();
    let mut missed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed && skipped.contains(result.id.as_str()))
        .map(|result| result.id.as_str())
        .collect();
    missed.sort_unstable();
    let mut failed_selected: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed && !skipped.contains(result.id.as_str()))
        .map(|result| result.id.as_str())
        .collect();
    failed_selected.sort_unstable();
    let passed = results.iter().filter(|result| result.passed).count();

    let mut lines = Vec::new();
    if let Some(warning) = plan.tracing.warning() {
        lines.push(warning);
    }
    lines.extend(warnings.iter().cloned());
    for id in &failed_selected {
        lines.push(format!("failed {id}  (it was selected)"));
    }
    for id in &missed {
        lines.push(format!("MISSED {id}"));
    }
    if missed.is_empty() {
        lines.push(format!(
            "audit: no failing unit was outside the selection ({} selected, {} skipped)",
            chosen.selected.len(),
            chosen.skipped.len()
        ));
    }
    let data = json!({
        "dry_run": false,
        "all": false,
        "audit": true,
        "traced": plan.tracing.traced(),
        "warning": plan.tracing.warning(),
        "units": plan.unit_count(),
        "selected": choices_json(&chosen.selected),
        "skipped": choices_json(&chosen.skipped),
        "results": results.iter().map(|result| json!({
            "id": result.id,
            "passed": result.passed,
            "seconds": result.seconds,
        })).collect::<Vec<_>>(),
        "passed": passed,
        "failed": results.len() - passed,
        "missed": missed,
        "failed_selected": failed_selected,
        "ok": missed.is_empty() && failed_selected.is_empty(),
    });
    let report = Report::new(COMMAND, data, lines.join("\n"));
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

/// Records the results of a run and keeps the pass store.
struct Recorder {
    store: PassStore,
    results: Vec<UnitResult>,
    warnings: Vec<String>,
    sha: String,
    at: String,
    last_save: Instant,
}

impl Recorder {
    fn new(repo: &Repo, plan: &Plan) -> Self {
        Self {
            store: plan.store.clone(),
            results: Vec::new(),
            warnings: Vec::new(),
            sha: repo.head_sha().unwrap_or_default(),
            at: timestamp_now(),
            last_save: Instant::now(),
        }
    }

    /// Saves the store when [`SAVE_INTERVAL`] has passed since the last save.
    fn save_now_and_then(&mut self) -> Result<(), PhaseError> {
        if self.last_save.elapsed() >= SAVE_INTERVAL {
            self.store.save()?;
            self.last_save = Instant::now();
        }
        Ok(())
    }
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
        for result in run_project(repo, ctx, entry.runner.as_ref(), project, &units)? {
            if let Some(choice) = plan.selection.get(&result.id) {
                recorder
                    .store
                    .record_result(choice, result.passed, &recorder.sha, &recorder.at);
            }
            recorder.results.push(result);
        }
        // Save after every project, so a later crash keeps the passes.
        recorder.store.save()?;
    }
    Ok(())
}

/// Runs `units` of `project` with `runner` in one go and returns one result
/// per unit, in the order of `units`.
fn run_project(
    repo: &Repo,
    ctx: &Ctx,
    runner: &dyn StackRunner,
    project: &Project,
    units: &[&TestUnit],
) -> Result<Vec<UnitResult>, PhaseError> {
    let reported = runner.run(repo.root(), project, units, ctx.echo())?;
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

/// One unit that runs alone under the tracer.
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
}

impl TracedJob<'_> {
    /// The folder the tracer writes its raw logs to.
    fn log_dir(&self) -> PathBuf {
        self.dir.join("log")
    }

    /// The options of a run of this unit: its folder and its variables.
    fn options(&self, echo: Echo) -> RunOptions {
        let options = RunOptions::new().cwd(&self.command.cwd).echo(echo);
        self.command
            .env
            .iter()
            .fold(options, |options, (key, value)| options.env(key, value))
    }
}

/// What one traced unit run gave back.
type JobOutcome = Result<(RunOutcome, TraceLog), PhaseError>;

/// Runs every selected unit alone under the tracer, up to `jobs` at a time,
/// and records each traced pass or failure. Units marked serial in the pass
/// store run after the parallel batch, one at a time. After a parallel batch,
/// clashes found in the traces mark both units serial, and any unit that failed
/// in the parallel batch goes through the retry ladder (alone traced, then
/// alone untraced). The units of a stack that cannot run one unit alone run
/// untraced afterwards and always run.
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

    let echo = ctx.echo();
    let mut traced: Vec<TracedJob<'_>> = Vec::new();
    let mut untraced: Vec<(usize, Vec<&TestUnit>)> = Vec::new();
    let mut build_failures: Vec<UnitResult> = Vec::new();
    for (index, units) in selected_by_project(plan) {
        let (Some(project), Some(entry)) = (plan.projects.get(index), owner(plan, index)) else {
            continue;
        };
        // Rust units run their test executables, built once per project.
        let rust_build = if project.stack == Stack::Rust {
            Some(RustBuild::build(
                root,
                project,
                &units,
                &plan.rust_args,
                echo,
            )?)
        } else {
            None
        };
        let mut plain = Vec::new();
        for unit in units {
            // The process id keeps the folders of runs in other worktrees,
            // which share the phase folder, apart.
            let dir = trace_root.join(format!("{pid}-{}", traced.len() + 1));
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
            match command {
                Some(command) => traced.push(TracedJob {
                    project: index,
                    unit,
                    command,
                    dir,
                    inputs,
                }),
                None => plain.push(unit),
            }
        }
        if !plain.is_empty() {
            untraced.push((index, plain));
        }
    }
    for result in build_failures {
        echo_line(ctx, &format_step_line(&result));
        recorder.store.record_fail(&result.id);
        recorder.results.push(result);
    }

    let (serial, parallel): (Vec<TracedJob<'_>>, Vec<TracedJob<'_>>) = traced
        .into_iter()
        .partition(|job| recorder.store.is_serial(&job.unit.id));

    let normalizer = Normalizer::new(&TraceRoots::for_repo(repo), &plan.universe);
    let workers = jobs.clamp(1, parallel.len().max(1));

    if workers > 1 {
        let mut failure: Option<PhaseError> = None;
        let mut batch_traces: Vec<(&str, trace::Observed)> = Vec::new();
        let mut failed_parallel: Vec<usize> = Vec::new();

        run_pool(
            &parallel,
            workers,
            tracers,
            Echo::Silent,
            |index, outcome| {
                let Some(job) = parallel.get(index) else {
                    return true;
                };
                let done = match outcome {
                    Ok((outcome, log)) => {
                        let observed = observe(&normalizer, &log, job);
                        batch_traces.push((job.unit.id.as_str(), observed.clone()));
                        match owner(plan, job.project) {
                            Some(entry) => {
                                let result = entry.runner.unit_result(
                                    job.unit,
                                    &job.command,
                                    &outcome,
                                    ctx.echo(),
                                );
                                if result.passed {
                                    echo_output(echo, &outcome);
                                    echo_line(ctx, &format_step_line(&result));
                                    record_traced_pass(
                                        repo,
                                        plan,
                                        &normalizer,
                                        job,
                                        &observed,
                                        recorder,
                                    );
                                    recorder.results.push(result);
                                    recorder.save_now_and_then()
                                } else {
                                    failed_parallel.push(index);
                                    Ok(())
                                }
                            }
                            None => Ok(()),
                        }
                    }
                    Err(error) => Err(error),
                };
                let _ = fs::remove_dir_all(&job.dir);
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
        for id in detect_clashes(&batch_traces) {
            recorder.store.mark_serial(&id);
        }

        // Retry ladder for units that failed in the parallel batch:
        // (a) run alone traced -> if it passes, it clashed: record pass + mark serial;
        // (b) if it fails alone traced -> run alone untraced -> if it passes,
        //     record untraceable with a warning and count as passed;
        // (c) if it also fails untraced -> real failure.
        if !failed_parallel.is_empty() {
            failed_parallel.sort_unstable();
            let tracer = tracers();
            for index in failed_parallel {
                let Some(job) = parallel.get(index) else {
                    continue;
                };
                run_alone_traced(
                    repo,
                    ctx,
                    plan,
                    &normalizer,
                    tracer.as_ref(),
                    untraced_runner,
                    job,
                    echo,
                    true,
                    recorder,
                )?;
            }
        }
    } else if !parallel.is_empty() {
        let tracer = tracers();
        for job in &parallel {
            run_alone_traced(
                repo,
                ctx,
                plan,
                &normalizer,
                tracer.as_ref(),
                untraced_runner,
                job,
                echo,
                false,
                recorder,
            )?;
        }
    }

    // Serial units run after the parallel batch, one at a time.
    if !serial.is_empty() {
        let tracer = tracers();
        for job in &serial {
            run_alone_traced(
                repo,
                ctx,
                plan,
                &normalizer,
                tracer.as_ref(),
                untraced_runner,
                job,
                echo,
                false,
                recorder,
            )?;
        }
    }

    for (index, units) in untraced {
        let (Some(project), Some(entry)) = (plan.projects.get(index), owner(plan, index)) else {
            continue;
        };
        let reason = format!(
            "the {} runner cannot run one unit alone under the tracer yet",
            project.stack
        );
        for result in run_project(repo, ctx, entry.runner.as_ref(), project, &units)? {
            if let Some(unit) = units.iter().find(|unit| unit.id == result.id) {
                let input = TracedPassInput {
                    unit,
                    toolchain: &project.toolchain,
                    universe: &plan.universe,
                    observations: BTreeMap::new(),
                    env: plan.env.clone(),
                    untraceable: Some(reason.clone()),
                    executable: None,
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
            recorder.results.push(result);
        }
        recorder.store.save()?;
    }
    Ok(())
}

/// Shared scheduling state for [`run_pool`].
struct PoolQueue {
    /// Indices of jobs not yet started, in submission order.
    pending: VecDeque<usize>,
    /// Projects of [`Stack::Dart`] jobs currently running; at most one Dart
    /// job per project runs at a time so parallel `flutter test` / `dart test`
    /// processes never race on the package's `build/` folder.
    busy_dart_projects: BTreeSet<usize>,
    /// Set when the receiver asks the pool to stop starting new jobs.
    stop: bool,
}

impl PoolQueue {
    fn new(len: usize) -> Self {
        Self {
            pending: (0..len).collect(),
            busy_dart_projects: BTreeSet::new(),
            stop: false,
        }
    }

    /// Takes the next runnable job index, skipping any `Stack::Dart` job whose
    /// project already has a job running.
    fn take_runnable(&mut self, jobs: &[TracedJob<'_>]) -> Option<usize> {
        let pos = self.pending.iter().position(|&index| {
            jobs.get(index).is_some_and(|job| {
                job.unit.stack != Stack::Dart || !self.busy_dart_projects.contains(&job.project)
            })
        })?;
        let index = self.pending.remove(pos)?;
        if let Some(job) = jobs.get(index)
            && job.unit.stack == Stack::Dart
        {
            self.busy_dart_projects.insert(job.project);
        }
        Some(index)
    }

    fn finish(&mut self, job: &TracedJob<'_>) {
        if job.unit.stack == Stack::Dart {
            self.busy_dart_projects.remove(&job.project);
        }
    }
}

/// Runs `jobs` on `workers` threads, each with its own tracer from `tracers`,
/// and hands every outcome to `done` on this thread as soon as it is there.
/// Jobs of [`Stack::Dart`] that share a project run one at a time, while units
/// of other stacks and other Dart projects still run in parallel.
/// When `done` returns `false` no further job starts; the running ones
/// finish and are handed over too.
fn run_pool(
    jobs: &[TracedJob<'_>],
    workers: usize,
    tracers: &TracerFactory,
    echo: Echo,
    mut done: impl FnMut(usize, JobOutcome) -> bool,
) {
    if jobs.is_empty() {
        return;
    }
    let queue = Mutex::new(PoolQueue::new(jobs.len()));
    let wake = Condvar::new();
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel::<(usize, JobOutcome)>();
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
                    let outcome = run_job(tracer.as_ref(), job, echo);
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

/// Runs one unit under `tracer` in a fresh folder of its own.
fn run_job(tracer: &dyn Tracer, job: &TracedJob<'_>, echo: Echo) -> JobOutcome {
    match fs::remove_dir_all(&job.dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let log_dir = job.log_dir();
    fs::create_dir_all(&log_dir)?;
    let options = job.options(echo);
    tracer.run(&job.command.command, &options, &log_dir)
}

/// Runs one unit without the tracer in a fresh folder of its own.
fn run_job_untraced(
    untraced: &UntracedRunner,
    job: &TracedJob<'_>,
    echo: Echo,
) -> Result<RunOutcome, PhaseError> {
    match fs::remove_dir_all(&job.dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    fs::create_dir_all(&job.dir)?;
    let options = job.options(echo);
    untraced(&job.command.command, &options)
}

/// Runs one unit alone under `tracer`; if it passes, records the traced pass
/// (and marks it serial when `mark_serial_on_pass` is true, meaning it failed
/// in a parallel batch and passed alone). If it fails alone under the tracer,
/// retries it alone without the tracer: a pass is recorded as untraceable
/// (`fails only under the tracer`) with a warning and counted as passed; a
/// failure is a real failure.
#[allow(clippy::too_many_arguments)]
fn run_alone_traced(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    normalizer: &Normalizer,
    tracer: &dyn Tracer,
    untraced: &UntracedRunner,
    job: &TracedJob<'_>,
    echo: Echo,
    mark_serial_on_pass: bool,
    recorder: &mut Recorder,
) -> Result<(), PhaseError> {
    let Some(entry) = owner(plan, job.project) else {
        return Ok(());
    };
    let (outcome, log) = run_job(tracer, job, echo)?;
    let result = entry
        .runner
        .unit_result(job.unit, &job.command, &outcome, ctx.echo());
    if result.passed {
        let observed = observe(normalizer, &log, job);
        echo_line(ctx, &format_step_line(&result));
        record_traced_pass(repo, plan, normalizer, job, &observed, recorder);
        if mark_serial_on_pass {
            recorder.store.mark_serial(&job.unit.id);
        }
        recorder.results.push(result);
    } else {
        retry_untraced(ctx, plan, untraced, job, echo, recorder)?;
    }
    let _ = fs::remove_dir_all(&job.dir);
    recorder.save_now_and_then()
}

/// Step (b) and (c) of the retry ladder: runs `job` alone without the tracer.
/// If it passes, records `untraceable: fails only under the tracer` with a
/// warning and counts the run as passed; if it fails, records a real failure.
fn retry_untraced(
    ctx: &Ctx,
    plan: &Plan,
    untraced: &UntracedRunner,
    job: &TracedJob<'_>,
    echo: Echo,
    recorder: &mut Recorder,
) -> Result<(), PhaseError> {
    let (Some(project), Some(entry)) = (plan.projects.get(job.project), owner(plan, job.project))
    else {
        return Ok(());
    };
    let outcome = run_job_untraced(untraced, job, echo)?;
    let result = entry
        .runner
        .unit_result(job.unit, &job.command, &outcome, ctx.echo());
    echo_line(ctx, &format_step_line(&result));
    if result.passed {
        let warning = format!(
            "warning: {} failed under the tracer but passed untraced (untraceable: {TRACER_ONLY_FAILURE_REASON})",
            job.unit.id
        );
        warn_line(ctx, &warning);
        recorder.warnings.push(warning);
        let input = TracedPassInput {
            unit: job.unit,
            toolchain: &project.toolchain,
            universe: &plan.universe,
            observations: BTreeMap::new(),
            env: plan.env.clone(),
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
    } else {
        recorder.store.record_fail(&job.unit.id);
    }
    recorder.results.push(result);
    Ok(())
}

/// Records a passing traced unit with its normalized, digested observations.
fn record_traced_pass(
    repo: &Repo,
    plan: &Plan,
    normalizer: &Normalizer,
    job: &TracedJob<'_>,
    observed: &trace::Observed,
    recorder: &mut Recorder,
) {
    let Some(project) = plan.projects.get(job.project) else {
        return;
    };
    let executable = job
        .inputs
        .executable
        .as_deref()
        .and_then(|exe| normalized_read(normalizer, exe));
    let (observations, digest_error) = match observation_digests(repo, plan, observed) {
        Ok(digests) => (digests, None),
        Err(error) => (
            BTreeMap::new(),
            Some(format!("its observations could not be digested: {error}")),
        ),
    };
    let input = TracedPassInput {
        unit: job.unit,
        toolchain: &project.toolchain,
        universe: &plan.universe,
        observations,
        env: plan.env.clone(),
        untraceable: observed.untraceable.clone().or(digest_error),
        executable: executable.as_deref(),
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

/// Records a traced result like [`PassStore::record_traced_result`], with the
/// inputs of the owner's `[test_select] global` files in the record (DEC-053):
/// the next selection compares the same inputs it computes now.
fn record_traced_result(
    store: &mut PassStore,
    plan: &Plan,
    input: TracedPassInput<'_>,
    passed: bool,
    sha: &str,
    at: &str,
) {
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
    store.record_pass(&id, record);
}

/// Finds units in a parallel batch that clashed: two units clash when one
/// wrote a path the other opened, listed (itself or its containing folder),
/// looked up or wrote. Normalized observations already drop paths under the
/// system temp dir.
fn detect_clashes(batch: &[(&str, trace::Observed)]) -> BTreeSet<String> {
    let mut written_by: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut touched_by: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut listed_by: BTreeMap<String, Vec<usize>> = BTreeMap::new();

    for (index, (_, observed)) in batch.iter().enumerate() {
        for obs in &observed.observations {
            let key = clash_key(obs.path());
            push_index(&mut touched_by, key.clone(), index);
            match obs {
                Observation::Written(_) => push_index(&mut written_by, key, index),
                Observation::Listed(_) => push_index(&mut listed_by, key, index),
                Observation::Read(_) | Observation::Absent(_) => {}
            }
        }
    }

    let mut clashing = BTreeSet::new();
    for (path, writers) in &written_by {
        if let Some(touchers) = touched_by.get(path) {
            mark_cross_clashes(batch, writers, touchers, &mut clashing);
        }
        if let Some(parent) = parent_dir(path)
            && let Some(listers) = listed_by.get(&parent)
        {
            mark_cross_clashes(batch, writers, listers, &mut clashing);
        }
    }
    clashing
}

fn push_index(map: &mut BTreeMap<String, Vec<usize>>, key: String, index: usize) {
    let list = map.entry(key).or_default();
    if list.last() != Some(&index) {
        list.push(index);
    }
}

fn mark_cross_clashes(
    batch: &[(&str, trace::Observed)],
    writers: &[usize],
    others: &[usize],
    clashing: &mut BTreeSet<String>,
) {
    let multi_writer = writers.len() >= 2;
    let single_writer = (writers.len() == 1)
        .then(|| writers.first().copied())
        .flatten();
    let mut writer_clashed = multi_writer;
    for &other in others {
        if multi_writer || single_writer.is_some_and(|w| w != other) {
            if let Some((id, _)) = batch.get(other) {
                clashing.insert((*id).to_string());
            }
            writer_clashed = true;
        }
    }
    if writer_clashed {
        for &writer in writers {
            if let Some((id, _)) = batch.get(writer) {
                clashing.insert((*id).to_string());
            }
        }
    }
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
/// unit's `inputs` (its executable and compile-time files, read before the
/// run), untraceable when the inputs are incomplete.
///
/// The unit's own inputs stay reads even when the run writes them (T-228): its
/// test file, and for Rust its executable and dep-info files. Every other path
/// the run wrote is an output ([`trace::OUTPUT`]), see [`observation_digests`].
fn observe(normalizer: &Normalizer, log: &TraceLog, job: &TracedJob<'_>) -> trace::Observed {
    let inputs = &job.inputs;
    let mut observed = if inputs.is_empty() {
        normalizer.normalize(log)
    } else {
        let mut log = log.clone();
        let files = inputs.files.iter().chain(inputs.executable.iter());
        log.opened
            .extend(files.map(|path| path.to_string_lossy().into_owned()));
        if let Some(reason) = &inputs.untraceable {
            log.mark_untraceable(reason.clone());
        }
        normalizer.normalize(&log)
    };
    keep_own_inputs(normalizer, &mut observed, job);
    observed
}

/// Puts back the reads of the unit's own inputs that the run also wrote: the
/// normalizer reports a path that was written as written only, and the self
/// check of `trace_contains_unit` needs the test file (or the executable) as a
/// read.
fn keep_own_inputs(normalizer: &Normalizer, observed: &mut trace::Observed, job: &TracedJob<'_>) {
    let mut own = TraceLog::default();
    let files = job.inputs.files.iter().chain(job.inputs.executable.iter());
    own.opened
        .extend(files.map(|path| path.to_string_lossy().into_owned()));
    let keep: BTreeSet<String> = normalizer
        .normalize(&own)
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
fn normalized_read(normalizer: &Normalizer, path: &std::path::Path) -> Option<String> {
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

/// The digest of every observation of one run. Repository files read during
/// the run keep the blob ids of the checkout from before the run. A path the
/// run wrote is an output, not an input (T-228): it is recorded as
/// [`trace::OUTPUT`], which matches whatever the path holds later, so a unit
/// whose own run (or another unit's run) rewrites a log, a lock or a cache
/// file is not "changed" by it. The observation itself stays in the record,
/// so the set of paths a unit touches is still known.
fn observation_digests(
    repo: &Repo,
    plan: &Plan,
    observed: &trace::Observed,
) -> Result<BTreeMap<Observation, String>, PhaseError> {
    let mut digests = trace::digest_all(
        observed.before_run(),
        &DigestContext::new(repo.root(), &plan.universe),
    )?;
    digests.extend(
        observed
            .after_run()
            .map(|obs| (obs.clone(), trace::OUTPUT.to_string())),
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

/// The failed result of a unit the runner did not report (a runner bug); its
/// `PHASE-STEP` line is printed here, since the runner did not print one.
fn missing_result(unit: &TestUnit, ctx: &Ctx) -> UnitResult {
    echo_line(ctx, &step_line(&unit.id, "failed", 0.0));
    UnitResult {
        id: unit.id.clone(),
        passed: false,
        seconds: 0.0,
    }
}

fn run_report(plan: &Plan, all: bool, results: &[UnitResult], warnings: &[String]) -> Report {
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
    if let Some(line) = no_history_line(plan) {
        human.push_str(&format!("\n{line}"));
    }
    for id in &failed {
        human.push_str(&format!("\n  failed {id}"));
    }
    let mut all_warnings: Vec<String> = Vec::new();
    if let Some(warning) = plan.tracing.warning() {
        all_warnings.push(warning);
    }
    all_warnings.extend(warnings.iter().cloned());
    if !all_warnings.is_empty() {
        human = format!("{}\n{human}", all_warnings.join("\n"));
    }
    let warning = if all_warnings.is_empty() {
        None
    } else {
        Some(all_warnings.join("\n"))
    };

    let data = json!({
        "dry_run": false,
        "all": all,
        "no_history": no_history_json(plan),
        "traced": plan.tracing.traced(),
        "warning": warning,
        "warnings": all_warnings,
        "units": plan.unit_count(),
        "selected": choices_json(&selection.selected),
        "skipped": choices_json(&selection.skipped),
        "results": results.iter().map(|result| json!({
            "id": result.id,
            "passed": result.passed,
            "seconds": result.seconds,
        })).collect::<Vec<_>>(),
        "passed": passed,
        "failed": failed.len(),
        "ok": failed.is_empty(),
    });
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
    if ctx.quiet {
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
