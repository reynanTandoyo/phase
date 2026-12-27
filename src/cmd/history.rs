//! `phase history`: prints the record of all delivery cycles (DEC-072) as short
//! text for an agent, or as JSON.
//!
//! Read only: it changes no state, takes no lane and works in every phase. The
//! record comes from [`crate::history`]; titles come from `todo` when it can be
//! read, and a failing `todo` only leaves them out.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::to_value;

use crate::cli::HistoryArgs;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::history::{
    CycleRecord, History, Outcome, Probe, Run, RunSelection, RunTarget, SharedWith, TaskRecord,
    Totals, history, parse_journal, totals,
};
use crate::integrity;
use crate::state::{ProbeOutcome, StampOutcome, StateStore};

/// The default list stays below this many characters.
const TEXT_BUDGET: usize = 7_800;
/// Tasks listed per cycle in the list view.
const LIST_TASKS: usize = 6;
/// Failed runs listed per cycle in the list view.
const LIST_FAILURES: usize = 2;
/// Lines of the output tail shown per failed run in the list view.
const LIST_TAIL_LINES: usize = 2;
/// Known names listed when `<which>` matches nothing.
const KNOWN_NAMES: usize = 20;
/// Most `passed_only_alone` steps shown in the totals text; JSON has all of them.
const TOTALS_ALONE_STEPS: usize = 10;

/// Titles and parent milestones of the entries of `todo`, by upper-case ID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Titles {
    entries: BTreeMap<String, (String, Option<String>)>,
}

impl Titles {
    /// Adds one entry: its ID, title and parent milestone.
    pub fn insert(&mut self, id: &str, title: &str, parent: Option<&str>) {
        self.entries.insert(
            id.to_ascii_uppercase(),
            (title.to_owned(), parent.map(str::to_ascii_uppercase)),
        );
    }

    fn title(&self, id: &str) -> Option<&str> {
        let (title, _) = self.entries.get(&id.to_ascii_uppercase())?;
        Some(title)
    }

    /// True when `id` is `wanted` or lies below the milestone `wanted`.
    fn is_under(&self, id: &str, wanted: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut next = Some(id.to_ascii_uppercase());
        while let Some(current) = next {
            if current.eq_ignore_ascii_case(wanted) {
                return true;
            }
            if !seen.insert(current.clone()) {
                break;
            }
            next = self
                .entries
                .get(&current)
                .and_then(|(_, parent)| parent.clone());
        }
        false
    }

    /// Reads the active and the archived entries with `program` in `dir`. A
    /// failing or missing `todo` gives what could be read, possibly nothing.
    pub fn load(program: &OsStr, dir: &Path) -> Self {
        let mut titles = Self::default();
        let base = ["list", "--status", "all", "--json", "--fields", "milestone"];
        // The archive first, so an active entry wins.
        for archive in [true, false] {
            let mut command = Command::new(program);
            command.args(base).current_dir(dir);
            if archive {
                command.arg("--archive");
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            let Ok(output) = command.output() else {
                break;
            };
            let Ok(list) = serde_json::from_slice::<TodoList>(&output.stdout) else {
                continue;
            };
            for task in list.data.map(|data| data.tasks).unwrap_or_default() {
                let parent = task.values.and_then(|values| values.milestone);
                titles.insert(&task.id, &task.title, parent.as_deref());
            }
        }
        titles
    }
}

#[derive(Deserialize)]
struct TodoList {
    data: Option<TodoData>,
}

#[derive(Deserialize)]
struct TodoData {
    #[serde(default)]
    tasks: Vec<TodoTask>,
}

#[derive(Deserialize)]
struct TodoTask {
    id: String,
    title: String,
    #[serde(default)]
    values: Option<TodoValues>,
}

#[derive(Deserialize)]
struct TodoValues {
    #[serde(default)]
    milestone: Option<String>,
}

#[derive(Serialize)]
struct HistoryData<'a> {
    integrity_ok: bool,
    mismatches: &'a [String],
    skipped_entries: usize,
    /// Cycles in the journal.
    total_cycles: usize,
    /// Cycles selected by `<which>`, or all of them.
    selected_cycles: usize,
    /// Over the selected cycles.
    totals: &'a Totals,
    /// Newest first.
    cycles: Vec<&'a CycleRecord>,
    /// The known titles of the IDs in `cycles`.
    titles: BTreeMap<String, String>,
}

/// Runs `phase history` in the repository at `ctx.dir`.
pub fn run(args: &HistoryArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    run_in(args, &repo, OsStr::new("todo"))
}

/// Runs `phase history` in `repo`, reading titles with the program `todo`.
pub fn run_in(args: &HistoryArgs, repo: &Repo, todo: &OsStr) -> Result<Report, PhaseError> {
    let store = StateStore::from_repo(repo);
    let raw = match std::fs::read(store.journal_path()) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let (entries, unreadable) = parse_journal(&raw);
    // A journal that cannot be checked is still shown, with the reason on top.
    let mismatches = integrity::diagnose(&store).unwrap_or_else(|error| vec![error.to_string()]);
    let mut record = history(&entries, Utc::now());
    record.skipped_entries += unreadable;
    let titles = if record.cycles.is_empty() {
        Titles::default()
    } else {
        Titles::load(todo, repo.root())
    };
    report(args, &record, &mismatches, &titles)
}

/// Builds the report of `phase history` from an already computed record.
pub fn report(
    args: &HistoryArgs,
    record: &History,
    mismatches: &[String],
    titles: &Titles,
) -> Result<Report, PhaseError> {
    // Newest first.
    let mut selected: Vec<&CycleRecord> = record.cycles.iter().rev().collect();
    let selected_totals;
    let detail = args.which.is_some();
    if let Some(which) = &args.which {
        selected = select(which, &selected, titles)?;
        let owned: Vec<CycleRecord> = selected.iter().rev().map(|c| (*c).clone()).collect();
        selected_totals = totals(&owned);
    } else {
        selected_totals = record.totals.clone();
    }
    let selected_count = selected.len();
    if !detail && !args.all {
        selected.truncate(args.limit.unwrap_or(10));
    }

    let mut head = Vec::new();
    if !mismatches.is_empty() {
        head.push(format!(
            "WARNING: the journal does not verify ({} mismatches); the record may be wrong. Run: phase repair --reason \"<why>\"",
            mismatches.len()
        ));
    }
    if record.skipped_entries > 0 {
        head.push(format!(
            "WARNING: {} journal entries could not be read and are left out",
            record.skipped_entries
        ));
    }
    if record.cycles.is_empty() {
        head.push("No cycles in the journal.".to_owned());
    } else {
        match &args.which {
            Some(which) => head.push(format!(
                "History of {which}: {selected_count} of {} cycles",
                record.cycles.len()
            )),
            None => head.push(format!("History: {selected_count} cycles")),
        }
        if !detail || selected_count > 1 {
            head.extend(render_totals(&selected_totals));
        }
    }
    let mut text = head.join("\n");

    // Only the plain default list is cut to the budget.
    let budget = (!detail && !args.all && args.limit.is_none()).then_some(TEXT_BUDGET);
    let mut shown = 0;
    for cycle in &selected {
        let block = if detail {
            render_detail(cycle, titles)
        } else {
            render_short(cycle, titles)
        };
        if let Some(budget) = budget
            && shown > 0
            && text.len() + block.len() > budget
        {
            break;
        }
        text.push_str("\n\n");
        text.push_str(&block);
        shown += 1;
    }
    selected.truncate(shown);
    if !detail && selected_count > 0 {
        let left = selected_count - shown;
        text.push_str("\n\n");
        if left > 0 {
            text.push_str(&format!(
                "Left out: {left} older cycles. See more: phase history --limit N, or --all.\n"
            ));
        }
        text.push_str(
            "Everything about one cycle: phase history last|<cycle id>|<task or milestone id>",
        );
    }

    let data = HistoryData {
        integrity_ok: mismatches.is_empty(),
        mismatches,
        skipped_entries: record.skipped_entries,
        total_cycles: record.cycles.len(),
        selected_cycles: selected_count,
        totals: &selected_totals,
        titles: known_titles(&selected, titles),
        cycles: selected,
    };
    let data = to_value(&data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))?;
    let mut report = Report::new("history", data, text);
    if !mismatches.is_empty() {
        report = report.with_next(vec!["phase repair --reason \"<why>\"".to_owned()]);
    }
    Ok(report)
}

/// The IDs a cycle worked on: its scope, tasks, adopted and deferred tasks.
fn worked_ids(cycle: &CycleRecord) -> impl Iterator<Item = &str> {
    cycle
        .scope
        .only
        .iter()
        .flatten()
        .map(String::as_str)
        .chain(cycle.tasks.iter().map(|task| task.id.as_str()))
        .chain(cycle.adopted.iter().map(|note| note.id.as_str()))
        .chain(cycle.deferred.iter().map(|note| note.id.as_str()))
}

/// The cycles (newest first) that `which` names.
fn select<'a>(
    which: &str,
    cycles: &[&'a CycleRecord],
    titles: &Titles,
) -> Result<Vec<&'a CycleRecord>, PhaseError> {
    let found: Vec<&CycleRecord> = if which.eq_ignore_ascii_case("last") {
        cycles.first().copied().into_iter().collect()
    } else {
        let by_id: Vec<&CycleRecord> = cycles
            .iter()
            .copied()
            .filter(|c| {
                c.id.as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(which))
            })
            .collect();
        if by_id.is_empty() {
            cycles
                .iter()
                .copied()
                .filter(|c| worked_ids(c).any(|id| titles.is_under(id, which)))
                .collect()
        } else {
            by_id
        }
    };
    if !found.is_empty() {
        return Ok(found);
    }
    let ids: Vec<&str> = cycles
        .iter()
        .filter_map(|c| c.id.as_deref())
        .take(KNOWN_NAMES)
        .collect();
    let mut tasks: Vec<&str> = Vec::new();
    for id in cycles.iter().flat_map(|c| worked_ids(c)) {
        if tasks.len() < KNOWN_NAMES && !tasks.contains(&id) {
            tasks.push(id);
        }
    }
    let known = if cycles.is_empty() {
        "the journal has no cycles".to_owned()
    } else {
        format!(
            "known: last; cycles (newest first): {}; tasks: {}",
            ids.join(", "),
            tasks.join(", ")
        )
    };
    Err(PhaseError::command_failed(format!(
        "no cycle matches {which:?}; {known}"
    )))
}

fn known_titles(cycles: &[&CycleRecord], titles: &Titles) -> BTreeMap<String, String> {
    cycles
        .iter()
        .flat_map(|c| {
            worked_ids(c).chain(c.scope.open_at_start.iter().flatten().map(String::as_str))
        })
        .filter_map(|id| Some((id.to_owned(), titles.title(id)?.to_owned())))
        .collect()
}

/// `45s`, `12m 30s` or `1h 2m 30s`.
fn duration(seconds: f64) -> String {
    let whole = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let (hours, minutes, secs) = (whole / 3600, whole % 3600 / 60, whole % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m {secs}s")
    } else if minutes > 0 {
        format!("{minutes}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn known_duration(seconds: Option<f64>) -> String {
    seconds.map_or_else(|| "unknown".to_owned(), duration)
}

/// Formats a memory size in bytes using binary units (GiB shown as GB, matching
/// Windows and `src/queue.rs`), e.g. `3.4 GB`, `512 MB`.
fn memory(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.0} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn known_cores(cores: Option<f64>) -> String {
    cores.map_or_else(|| "cores unknown".to_owned(), |c| format!("{c:.1} cores"))
}

fn known_memory(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "memory unknown".to_owned(), memory)
}

fn known_shared_with(shared_with: Option<&[SharedWith]>) -> String {
    let Some(items) = shared_with else {
        return "shared unknown".to_owned();
    };
    if items.is_empty() {
        return "alone".to_owned();
    }
    let mut labels: Vec<String> = Vec::new();
    for item in items {
        let label = format!(
            "{} ({})",
            or_unknown(item.project.as_deref()),
            or_unknown(item.target.as_deref())
        );
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    format!("beside {}", labels.join(", "))
}

fn or_unknown(value: Option<&str>) -> &str {
    value.unwrap_or("unknown")
}

fn date(rfc3339: &str) -> String {
    DateTime::parse_from_rfc3339(rfc3339).map_or_else(
        |_| rfc3339.to_owned(),
        |time| {
            time.with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M UTC")
                .to_string()
        },
    )
}

/// At most `max` characters of `text`, marked with `...` when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max).collect();
    short.push_str("...");
    short
}

/// `T-1 Title`, or only the ID without a title.
fn named(id: &str, titles: &Titles, max: usize) -> String {
    titles.title(id).map_or_else(
        || id.to_owned(),
        |title| format!("{id} {}", cut(title, max)),
    )
}

fn outcome(cycle: &CycleRecord) -> String {
    match cycle.outcome {
        Some(Outcome::Clean) => "clean".to_owned(),
        Some(Outcome::BugsFiled) => "bugs filed".to_owned(),
        Some(Outcome::SwitchedOff) => "switched off".to_owned(),
        Some(Outcome::Replaced) => "replaced".to_owned(),
        Some(Outcome::Running) => cycle.current.map_or_else(
            || "running".to_owned(),
            |phase| format!("running in {phase}"),
        ),
        None => "unknown".to_owned(),
    }
}

/// What the cycle was started for. `max` limits the IDs listed.
fn purpose(cycle: &CycleRecord, titles: &Titles, max: usize) -> String {
    let list = |ids: &[String]| {
        let mut parts: Vec<String> = ids
            .iter()
            .take(max)
            .map(|id| named(id, titles, 50))
            .collect();
        if ids.len() > max {
            parts.push(format!("{} more", ids.len() - max));
        }
        parts.join("; ")
    };
    let scope = &cycle.scope;
    let mut text = match (&scope.only, &scope.open_at_start) {
        (Some(only), _) if !only.is_empty() => list(only),
        (_, Some(open)) if !open.is_empty() => format!("all open tasks: {}", list(open)),
        (Some(_), Some(_)) => "all tasks, none open at start".to_owned(),
        _ => "unknown".to_owned(),
    };
    if let Some(exclude) = scope.exclude.as_deref().filter(|ids| !ids.is_empty()) {
        text.push_str(&format!(" (without {})", list(exclude)));
    }
    text
}

fn times_line(cycle: &CycleRecord) -> String {
    let times = &cycle.times;
    format!(
        "Time: total {}; code {}, test {}, build {}, live test {}; waited {}",
        duration(times.total),
        duration(times.code),
        duration(times.test),
        duration(times.build),
        duration(times.live_test),
        known_duration(cycle.waited.total)
    )
}

fn target_name(target: RunTarget) -> &'static str {
    match target {
        RunTarget::Test => "test",
        RunTarget::Build => "build",
        RunTarget::LiveCheck => "live check",
    }
}

fn result_name(result: Option<StampOutcome>) -> &'static str {
    match result {
        Some(StampOutcome::Pass) => "passed",
        Some(StampOutcome::Fail) => "failed",
        None => "unknown",
    }
}

/// Why a run failed, in fixed words.
fn failure_reason(run: &Run) -> String {
    let mut parts = vec![
        run.exit_code
            .map_or_else(|| "exit unknown".to_owned(), |code| format!("exit {code}")),
    ];
    if let Some(stage) = &run.failed_stage {
        parts.push(format!("stage {stage}"));
    }
    match &run.failed_steps {
        Some(steps) if !steps.is_empty() => {
            parts.push(format!("steps {}", cut(&steps.join(", "), 120)));
        }
        Some(_) => {}
        None => parts.push("steps unknown".to_owned()),
    }
    let checks: Vec<&str> = run
        .failed_checks
        .iter()
        .flatten()
        .filter_map(|check| check.task.as_deref())
        .collect();
    if !checks.is_empty() {
        parts.push(format!("task checks {}", cut(&checks.join(", "), 80)));
    }
    parts.join(", ")
}

fn tail_lines(run: &Run, lines: usize, width: usize) -> Vec<String> {
    text_tail_lines(run.output_tail.as_deref(), lines, width)
}

fn text_tail_lines(text: Option<&str>, lines: usize, width: usize) -> Vec<String> {
    let all: Vec<&str> = text
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|line| cut(line.trim_end(), width))
        .collect()
}

fn probe_outcome_name(outcome: Option<ProbeOutcome>) -> &'static str {
    match outcome {
        Some(ProbeOutcome::Pass) => "passed",
        Some(ProbeOutcome::Fail) => "failed",
        Some(ProbeOutcome::TimedOut) => "timed out",
        None => "unknown",
    }
}

fn task_model(task: &TaskRecord) -> String {
    match (&task.runner, &task.model) {
        (None, None) => "model unknown".to_owned(),
        (runner, model) => format!(
            "{} {} {}",
            or_unknown(runner.as_deref()),
            or_unknown(model.as_deref()),
            or_unknown(task.effort.as_deref())
        ),
    }
}

fn level(value: Option<u8>) -> String {
    value.map_or_else(|| "unknown".to_owned(), |level| level.to_string())
}

fn render_totals(totals: &Totals) -> Vec<String> {
    let o = &totals.outcomes;
    let t = &totals.times;
    let stat = |name: &str, s: &crate::history::TimeStats| {
        format!(
            "{name} {} / {}",
            known_duration(s.median_seconds),
            known_duration(s.longest_seconds)
        )
    };
    let failed = &totals.failed_runs;
    let shared = &totals.shared_runs;
    let mut lines = vec![
        format!(
            "Outcomes: clean {}, bugs filed {}, switched off {}, replaced {}, running {}, unknown {}",
            o.clean, o.bugs_filed, o.switched_off, o.replaced, o.running, o.unknown
        ),
        format!(
            "Median / longest time: {}; {}; {}; {}; {}",
            stat("total", &t.total),
            stat("code", &t.code),
            stat("test", &t.test),
            stat("build", &t.build),
            stat("live test", &t.live_test)
        ),
        format!(
            "Waited {}; first test run passed in {} of {} cycles; failed runs: test {}, build {}, live check {}",
            known_duration(totals.waited.total),
            totals.first_try_test_passes,
            totals.tested_cycles,
            failed.test,
            failed.build,
            failed.live_check
        ),
        format!(
            "Shared runs: {}; test failures: {} of {} shared, {} of {} unshared",
            shared.shared,
            shared.shared_test_failures,
            shared.shared_tests,
            shared.unshared_test_failures,
            shared.unshared_tests
        ),
    ];
    if !totals.passed_only_alone.is_empty() {
        let shown: Vec<String> = totals
            .passed_only_alone
            .iter()
            .take(TOTALS_ALONE_STEPS)
            .map(|entry| format!("{} ({})", entry.step, entry.count))
            .collect();
        let more = totals
            .passed_only_alone
            .len()
            .saturating_sub(TOTALS_ALONE_STEPS);
        let tail = if more > 0 {
            format!("; {more} more: phase history --json")
        } else {
            String::new()
        };
        lines.push(format!("Passed only alone: {}{tail}", shown.join(", ")));
    }
    for model in totals.models.iter().take(6) {
        lines.push(format!(
            "Model {} {}: {} tasks, median {}, repeated dispatches {}",
            or_unknown(model.runner.as_deref()),
            or_unknown(model.model.as_deref()),
            model.tasks,
            known_duration(model.median_seconds),
            model.repeated_dispatches
        ));
    }
    if totals.models.len() > 6 {
        lines.push(format!(
            "{} more models: phase history --json",
            totals.models.len() - 6
        ));
    }
    lines
}

fn header(cycle: &CycleRecord) -> String {
    format!(
        "Cycle {} | {} | outcome {}",
        or_unknown(cycle.id.as_deref()),
        date(&cycle.started_at),
        outcome(cycle)
    )
}

fn render_short(cycle: &CycleRecord, titles: &Titles) -> String {
    let mut lines = vec![
        header(cycle),
        format!("  For: {}", purpose(cycle, titles, 3)),
        format!("  {}", times_line(cycle)),
    ];
    let runs = |target| {
        let of_target = cycle.runs.iter().filter(|run| run.target == target);
        let failed = of_target
            .clone()
            .filter(|run| run.result == Some(StampOutcome::Fail))
            .count();
        let total = of_target.count();
        if failed > 0 {
            format!("{total} ({failed} failed)")
        } else {
            total.to_string()
        }
    };
    lines.push(format!(
        "  Runs: test {}, build {}, live check {}",
        runs(RunTarget::Test),
        runs(RunTarget::Build),
        runs(RunTarget::LiveCheck)
    ));
    lines.extend(cycle_selection_line(cycle));
    lines.extend(probes_line(cycle));
    let failures: Vec<&Run> = cycle
        .runs
        .iter()
        .filter(|run| run.result == Some(StampOutcome::Fail))
        .collect();
    // The newest failures are the useful ones.
    for run in &failures[failures.len().saturating_sub(LIST_FAILURES)..] {
        lines.push(format!(
            "  Failed {}: {}",
            target_name(run.target),
            failure_reason(run)
        ));
        for line in tail_lines(run, LIST_TAIL_LINES, 100) {
            lines.push(format!("    output: {line}"));
        }
    }
    for task in cycle.tasks.iter().take(LIST_TASKS) {
        lines.push(format!(
            "  Task {}: {}, {}",
            named(&task.id, titles, 50),
            task_model(task),
            known_duration(task.seconds)
        ));
    }
    if cycle.tasks.len() > LIST_TASKS {
        lines.push(format!(
            "  {} more tasks: phase history {}",
            cycle.tasks.len() - LIST_TASKS,
            cycle.id.as_deref().unwrap_or("<cycle id>")
        ));
    }
    lines.extend(later_runs_line(cycle));
    lines.join("\n")
}

/// Formats a picked share `0.0..=1.0` as a rounded percentage such as `13%`.
fn format_share(share: Option<f64>) -> Option<String> {
    let ratio = share?;
    if !ratio.is_finite() {
        return None;
    }
    let percent = (ratio * 100.0).round().clamp(0.0, 100.0) as u64;
    Some(format!("{percent}%"))
}

/// One line summarizing how many tests `phase test-changed` picked across a
/// cycle (DEC-079). `None` when no test run recorded a selection.
fn cycle_selection_line(cycle: &CycleRecord) -> Option<String> {
    let sel = cycle.test_selection.as_ref()?;
    let mut notes: Vec<String> = Vec::new();
    if let Some(pct) = format_share(sel.share) {
        notes.push(pct);
    }
    if sel.all_runs > 0 {
        if sel.all_runs == sel.runs {
            notes.push("all tests".to_owned());
        } else {
            notes.push(format!(
                "{} of {} runs with all tests",
                sel.all_runs, sel.runs
            ));
        }
    }
    let stacks = (sel.stacks.len() > 1).then(|| {
        sel.stacks
            .iter()
            .map(|(name, counts)| format!("{name} {}/{}", counts.picked, counts.units))
            .collect::<Vec<_>>()
            .join(", ")
    });
    let tail = match (notes.is_empty(), stacks) {
        (true, None) => String::new(),
        (false, None) => format!(" ({})", notes.join(", ")),
        (true, Some(stacks)) => format!(" ({stacks})"),
        (false, Some(stacks)) => format!(" ({}; {stacks})", notes.join(", ")),
    };
    Some(format!(
        "  Tests: {} of {} picked, {} skipped{tail}",
        sel.picked, sel.units, sel.skipped
    ))
}

/// Detail lines for what `phase test-changed` picked in one test run (DEC-079).
fn run_selection_lines(selection: &RunSelection) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    if let Some(pct) = format_share(selection.share) {
        notes.push(pct);
    }
    let whole_run = selection.ran_all_tests();
    if whole_run {
        if selection.audit {
            notes.push("all tests, audit".to_owned());
        } else {
            notes.push("all tests".to_owned());
        }
    }
    let tail = if notes.is_empty() {
        String::new()
    } else {
        format!(" ({})", notes.join(", "))
    };
    let mut lines = vec![format!(
        "    Tests: {} of {} picked, {} skipped{tail}",
        selection.picked, selection.units, selection.skipped
    )];
    if selection.stacks.len() > 1 {
        for (name, counts) in &selection.stacks {
            let mut stack_notes: Vec<String> = Vec::new();
            let stack_share =
                (counts.units > 0).then(|| counts.picked as f64 / counts.units as f64);
            if let Some(pct) = format_share(stack_share) {
                stack_notes.push(pct);
            }
            if !whole_run && selection.whole.contains(name) {
                if selection.audit {
                    stack_notes.push("all tests, audit".to_owned());
                } else {
                    stack_notes.push("all tests".to_owned());
                }
            }
            let stack_tail = if stack_notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", stack_notes.join(", "))
            };
            lines.push(format!(
                "      {name}: {} of {} picked, {} skipped{stack_tail}",
                counts.picked, counts.units, counts.skipped
            ));
        }
    }
    lines
}

/// One line summarizing all `phase run probe` runs of a cycle (DEC-076).
fn probes_line(cycle: &CycleRecord) -> Option<String> {
    if cycle.probes.is_empty() {
        return None;
    }
    let total = cycle.probes.len();
    let passed = cycle
        .probes
        .iter()
        .filter(|probe| probe.outcome == Some(ProbeOutcome::Pass))
        .count();
    let failed = cycle
        .probes
        .iter()
        .filter(|probe| probe.outcome == Some(ProbeOutcome::Fail))
        .count();
    let timed_out = cycle
        .probes
        .iter()
        .filter(|probe| probe.outcome == Some(ProbeOutcome::TimedOut))
        .count();
    let mut parts = Vec::new();
    if passed > 0 {
        parts.push(format!("{passed} passed"));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if timed_out > 0 {
        parts.push(format!("{timed_out} timed out"));
    }
    let summary = if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    };
    let total_secs: f64 = cycle.probes.iter().filter_map(|probe| probe.seconds).sum();
    let any_duration = cycle.probes.iter().any(|probe| probe.seconds.is_some());
    let time = if any_duration {
        format!(", total {}", duration(total_secs))
    } else {
        String::new()
    };
    Some(format!("  Probes: {total}{summary}{time}"))
}

/// One line for the plain runs after a cycle: the newest result of each target.
fn later_runs_line(cycle: &CycleRecord) -> Option<String> {
    let parts: Vec<String> = [RunTarget::Test, RunTarget::Build, RunTarget::LiveCheck]
        .into_iter()
        .filter_map(|target| {
            let run = cycle.later_runs.iter().rfind(|run| run.target == target)?;
            let commit = run.commit.as_deref();
            Some(format!(
                "{} {} at {}",
                target_name(target),
                result_name(run.result),
                or_unknown(commit.map(|sha| sha.get(..7).unwrap_or(sha)))
            ))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "  Later runs ({}): {}",
            cycle.later_runs.len(),
            parts.join(", ")
        )
    })
}

fn render_detail(cycle: &CycleRecord, titles: &Titles) -> String {
    let mut lines = vec![
        header(cycle),
        format!("  For: {}", purpose(cycle, titles, usize::MAX)),
        format!(
            "  Started {}; ended {}",
            date(&cycle.started_at),
            cycle
                .ended_at
                .as_deref()
                .map_or_else(|| "not yet, still running".to_owned(), date)
        ),
        format!("  {}", times_line(cycle)),
        format!(
            "  Waited for compute {}, for live {}",
            known_duration(cycle.waited.compute),
            known_duration(cycle.waited.live)
        ),
    ];
    for task in &cycle.tasks {
        lines.push(format!(
            "  Task {}: level {}, {}, time {}, dispatches {}, commit {}",
            named(&task.id, titles, 100),
            level(task.level),
            task_model(task),
            known_duration(task.seconds),
            task.dispatches,
            or_unknown(task.commit.as_deref())
        ));
        for attempt in &task.attempts {
            lines.push(format!(
                "    Attempt: dispatched {}, level {}, {} {} {}, time {}, lands {}",
                attempt
                    .dispatched_at
                    .as_deref()
                    .map_or_else(|| "unknown".to_owned(), date),
                level(attempt.level),
                or_unknown(attempt.runner.as_deref()),
                or_unknown(attempt.model.as_deref()),
                or_unknown(attempt.effort.as_deref()),
                known_duration(attempt.seconds),
                attempt.lands.len()
            ));
            for land in &attempt.lands {
                let check = land.land_check.as_ref();
                let reason = check
                    .and_then(|c| c.reason.as_deref())
                    .map_or_else(String::new, |reason| format!(" ({reason})"));
                lines.push(format!(
                    "      Landed {}, commit {}, land check {}{reason}",
                    date(&land.at),
                    or_unknown(land.commit.as_deref()),
                    or_unknown(check.and_then(|c| c.status.as_deref()))
                ));
            }
        }
    }
    for (label, notes) in [("Adopted", &cycle.adopted), ("Deferred", &cycle.deferred)] {
        for note in notes {
            let title = titles.title(&note.id).or(note.title.as_deref());
            lines.push(format!(
                "  {label} {} {}: {}",
                note.id,
                title.unwrap_or_default(),
                or_unknown(note.reason.as_deref())
            ));
        }
    }
    for run in &cycle.runs {
        lines.extend(run_detail("Run", run));
    }
    for probe in &cycle.probes {
        lines.extend(probe_detail(probe));
    }
    for run in &cycle.later_runs {
        lines.extend(run_detail("Later run", run));
    }
    for back in &cycle.returns_to_code {
        let cause = match back.cause {
            crate::history::ReturnCause::Back => "phase back",
            crate::history::ReturnCause::BuildFailed => "build failed",
            crate::history::ReturnCause::Forced => "forced",
        };
        lines.push(format!(
            "  Returned to CODE {}: {cause}, reason {}",
            date(&back.at),
            or_unknown(back.reason.as_deref())
        ));
    }
    for forced in &cycle.forced_changes {
        lines.push(format!(
            "  Forced {} to {} at {}: reason {}",
            forced
                .from
                .map_or_else(|| "unknown".to_owned(), |phase| phase.to_string()),
            forced.to,
            date(&forced.at),
            or_unknown(forced.reason.as_deref())
        ));
    }
    lines.join("\n")
}

/// Everything about one run, headed by `label`.
fn run_detail(label: &str, run: &Run) -> Vec<String> {
    let mut lines = Vec::new();
    let retry_time = run.retry_alone_seconds.map_or_else(String::new, |secs| {
        format!(", retry alone {}", duration(secs))
    });
    lines.push(format!(
        "  {label} {}: {} at {}, time {}{retry_time}, waited {}, {}, {}, {}, commit {}",
        target_name(run.target),
        result_name(run.result),
        date(&run.ended_at),
        known_duration(run.seconds),
        known_duration(run.waited_seconds),
        known_cores(run.average_cores),
        known_memory(run.peak_memory_bytes),
        known_shared_with(run.shared_with.as_deref()),
        or_unknown(run.commit.as_deref())
    ));
    if let Some(command) = &run.command {
        lines.push(format!("    Command: {command}"));
    }
    for stage in run.stages.iter().flatten() {
        lines.push(format!(
            "    Stage {}: {}, time {}",
            or_unknown(stage.name.as_deref()),
            match stage.passed {
                Some(true) => "passed",
                Some(false) => "failed",
                None => "unknown",
            },
            known_duration(stage.seconds)
        ));
    }
    if let Some(selection) = &run.selection {
        lines.extend(run_selection_lines(selection));
    }
    if run.target == RunTarget::Test {
        lines.push(format!(
            "    Task checks time {}",
            known_duration(run.checks_seconds)
        ));
    }
    for check in run.failed_checks.iter().flatten() {
        lines.push(format!(
            "    Failed task check {}: {}",
            or_unknown(check.task.as_deref()),
            or_unknown(check.last_line.as_deref())
        ));
    }
    if let Some(given) = run.checks_given_back.as_ref().filter(|g| !g.is_empty()) {
        lines.push(format!("    Given back: {}", given.join(", ")));
    }
    if let Some(alone) = run.passed_only_alone.as_ref().filter(|a| !a.is_empty()) {
        lines.push(format!("    Passed only alone: {}", alone.join(", ")));
    }
    if let Some(warnings) = run.warnings.as_ref().filter(|w| !w.is_empty()) {
        lines.push(format!("    Warnings: {}", warnings.join("; ")));
    }
    if run.result == Some(StampOutcome::Fail) {
        lines.push(format!("    Why: {}", failure_reason(run)));
        for line in tail_lines(run, 30, 300) {
            lines.push(format!("    output: {line}"));
        }
    }
    lines
}

/// Everything about one `phase run probe` measurement (DEC-076).
fn probe_detail(probe: &Probe) -> Vec<String> {
    let mut lines = Vec::new();
    let who = match &probe.task {
        Some(task) => format!("{} ({task})", probe.agent),
        None => probe.agent.clone(),
    };
    let phase = probe
        .phase
        .map_or_else(String::new, |phase| format!(" in {phase}"));
    let exit = probe
        .exit_code
        .map_or_else(String::new, |code| format!(", exit {code}"));
    let cpu = probe.cpu_seconds.map_or_else(
        || "cpu unknown".to_owned(),
        |secs| format!("cpu {}", duration(secs)),
    );
    lines.push(format!(
        "  Probe{phase}: {} at {} by {who}{exit}, time {}, waited {}, {cpu}, {}, {}",
        probe_outcome_name(probe.outcome),
        date(&probe.at),
        known_duration(probe.seconds),
        known_duration(probe.waited_seconds),
        known_cores(probe.average_cores),
        known_memory(probe.peak_memory_bytes),
    ));
    if let Some(reason) = &probe.reason {
        lines.push(format!("    Reason: {reason}"));
    }
    if let Some(command) = &probe.command {
        lines.push(format!("    Command: {command}"));
    }
    if matches!(
        probe.outcome,
        Some(ProbeOutcome::Fail | ProbeOutcome::TimedOut)
    ) {
        for line in text_tail_lines(probe.output_tail.as_deref(), 30, 300) {
            lines.push(format!("    output: {line}"));
        }
    }
    lines
}
