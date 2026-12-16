//! Implementation of `phase test-changed` (T-185, M23).
//!
//! The command a project puts in `test_cmd`. It builds the [`FileUniverse`] of
//! the checkout, discovers the projects of every registered stack
//! ([`select::registry`]), selects the units whose inputs changed since they
//! last passed ([`select::select`]), runs the selected units per project with
//! the stack's runner (streaming the output), records every result in the
//! pass store and prints a `PHASE-STEP <id> skipped 0` line for each skipped
//! unit, so `phase run test` sees every unit.
//!
//! - `--dry-run` prints the selection and runs nothing.
//! - `--explain <path>...` prints every unit whose inputs contain the path
//!   and why. It runs nothing either.
//! - `--all` selects every unit.
//!
//! Phase rule: running tests is refused in `CODE`; `--dry-run` and
//! `--explain` are allowed in every phase. With no cycle running (`OFF` or
//! `DONE`) everything is allowed.
//!
//! The exit code is 1 when any unit failed and 0 otherwise. The report of a
//! failed run is still printed (see [`Report::with_failure`]).

use std::collections::BTreeSet;
use std::io::{self, Write};

use serde_json::{Value, json};

use crate::accepted;
use crate::cli::TestChangedArgs;
use crate::cmd::{Ctx, Report};
use crate::config::{self, CompiledConfig, PhaseConfig};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::Echo;
use crate::select::store::{PassStore, timestamp_now};
use crate::select::{
    self, Choice, Deps, FileUniverse, Project, Selection, TestUnit, UnitResult, default_ignore,
    in_dir, is_ignored,
};
use crate::state::{PhaseKind, StateStore};

/// The command name in the JSON envelope.
const COMMAND: &str = "test-changed";

/// A placeholder `live_check_cmd` for the built-in config used when a
/// repository has no `phase.toml` (the field is required, the command is not
/// used).
const NO_CONFIG_LIVE_CHECK: &str = "true";

/// Runs `phase test-changed`.
pub fn run(args: &TestChangedArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let state = StateStore::from_repo(&repo).read_unlocked()?;
    let explaining = !args.explain.is_empty();
    let runs_tests = !args.dry_run && !explaining;
    if runs_tests && state.phase == PhaseKind::Code {
        return Err(code_refusal());
    }
    let config = load_config(&repo, state.phase)?;
    let plan = Plan::build(&repo, &config, args.all)?;

    if explaining {
        return Ok(explain_report(&plan, &args.explain));
    }
    if args.dry_run {
        return Ok(dry_run_report(&plan, args.all));
    }
    run_selected(&repo, ctx, &plan, args.all)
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

/// Everything the selection needs and produced.
struct Plan {
    universe: FileUniverse,
    entries: Vec<select::StackEntry>,
    /// The discovered projects, in registry order.
    projects: Vec<Project>,
    /// For every project the index of its stack in `entries`.
    owners: Vec<usize>,
    ignore: Vec<String>,
    store: PassStore,
    selection: Selection,
}

impl Plan {
    fn build(repo: &Repo, config: &CompiledConfig, all: bool) -> Result<Self, PhaseError> {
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
        add_global_files(&mut projects, &universe, config.test_select_global());

        let mut ignore = default_ignore(config.clean_ignore());
        ignore.extend(config.test_select_ignore().iter().cloned());

        let store = PassStore::load(&repo.phase_dir())?;
        let selection = select::select(
            &projects,
            &universe,
            &ignore,
            config.test_select_separate(),
            &store,
            all,
        );
        Ok(Self {
            universe,
            entries,
            projects,
            owners,
            ignore,
            store,
            selection,
        })
    }

    fn unit_count(&self) -> usize {
        self.selection.selected.len() + self.selection.skipped.len()
    }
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
    let human = selection_text(&plan.selection, plan.unit_count());
    let data = json!({
        "dry_run": true,
        "all": all,
        "units": plan.unit_count(),
        "selected": choices_json(&plan.selection.selected),
        "skipped": choices_json(&plan.selection.skipped),
        "results": [],
    });
    Report::new(COMMAND, data, human).with_next(vec!["phase test-changed".to_string()])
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
                "selected": hit.selected,
                "reason": hit.reason,
            })).collect::<Vec<_>>(),
        }));
    }
    let data = json!({ "explain": entries });
    Report::new(COMMAND, data, human.join("\n"))
        .with_next(vec!["phase test-changed --dry-run".to_string()])
}

/// One unit that has the explained path among its inputs.
struct Hit {
    id: String,
    why: &'static str,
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
            if !choice.inputs.contains_key(path) {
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
                why: input_kind(project, unit, path),
                selected,
                reason,
                decision,
            });
        }
    }
    hits.sort_by(|a, b| a.id.cmp(&b.id));
    hits
}

/// How `path` became an input of `unit`.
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

fn run_selected(repo: &Repo, ctx: &Ctx, plan: &Plan, all: bool) -> Result<Report, PhaseError> {
    let echo = if ctx.json { Echo::Stderr } else { Echo::Split };
    let selection = &plan.selection;

    echo_line(ctx, &selection_text(selection, plan.unit_count()));
    for choice in &selection.skipped {
        echo_line(ctx, &step_line(&choice.id, "skipped", 0.0));
    }

    let wanted: BTreeSet<&str> = selection.selected_ids().into_iter().collect();
    let sha = repo.head_sha().unwrap_or_default();
    let at = timestamp_now();
    let mut store = plan.store.clone();
    let mut results: Vec<UnitResult> = Vec::new();
    let mut failure: Option<PhaseError> = None;

    for (index, project) in plan.projects.iter().enumerate() {
        let units: Vec<&TestUnit> = project
            .units
            .iter()
            .filter(|unit| wanted.contains(unit.id.as_str()))
            .collect();
        if units.is_empty() {
            continue;
        }
        let Some(entry) = plan.owners.get(index).and_then(|i| plan.entries.get(*i)) else {
            continue;
        };
        match entry.runner.run(repo.root(), project, &units, echo) {
            Ok(reported) => {
                for unit in &units {
                    let result = reported
                        .iter()
                        .find(|result| result.id == unit.id)
                        .cloned()
                        .unwrap_or_else(|| missing_result(unit, ctx));
                    if let Some(choice) = selection.get(&unit.id) {
                        store.record_result(choice, result.passed, &sha, &at);
                    }
                    results.push(result);
                }
                // Save after every project, so a later crash keeps the passes.
                if let Err(error) = store.save() {
                    failure = Some(error);
                    break;
                }
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    if let Some(error) = failure {
        // Keep the passes recorded so far; the original error is the one to report.
        let _ = store.save();
        return Err(error);
    }

    Ok(run_report(plan, all, &results))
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

fn run_report(plan: &Plan, all: bool, results: &[UnitResult]) -> Report {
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
    for id in &failed {
        human.push_str(&format!("\n  failed {id}"));
    }

    let data = json!({
        "dry_run": false,
        "all": all,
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

/// Prints a line to stdout, or to stderr with `--json` so stdout keeps only
/// the JSON envelope.
fn echo_line(ctx: &Ctx, line: &str) {
    let _ = if ctx.json {
        let mut err = io::stderr().lock();
        writeln!(err, "{line}").and_then(|()| err.flush())
    } else {
        let mut out = io::stdout().lock();
        writeln!(out, "{line}").and_then(|()| out.flush())
    };
}
