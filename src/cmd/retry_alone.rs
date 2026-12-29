//! The repeat of failed test steps in the same `phase run test` (DEC-101).
//!
//! With `retry_failed_alone = true`, the failed steps of `test_cmd` that no
//! accepted baseline excuses run once more, at once, in the seat of the compute
//! lane that the run already holds. Only when a step fails again and another
//! project was beside the run, they run a second time without a neighbour. A
//! step reported as ok in a repeat passed only in a repeat. This is the one
//! exception to the rule of DEC-074 that a shared failure stays a failure.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::cmd::Ctx;
use crate::cmd::run::{
    ChangedFiles, CheckReport, RunUsage, Turn, changed_by_command, changed_files_options,
    echo_line, format_duration, load_config_and_state, merge_steps, output_tail,
};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::{Repo, is_clean_ignored};
use crate::runner::{self, RunOptions, RunOutcome};
use crate::state::{CycleState, PhaseKind, RetryRecord, StateStore};
use crate::steps::{self, StepList, StepResult, StepStatus};
use crate::todo_cli::PendingCheck;
use crate::worktree_ops::{self, quote_arg};

/// Set to `1` for `test_cmd` in the second run only.
pub const RETRY_ALONE_VAR: &str = "PHASE_RETRY_ALONE";

/// Set in the repeat of failed steps to the time at which this `phase run test`
/// began (RFC 3339, UTC, seconds precision, matching `PassRecord::at`).
pub const RUN_STARTED_AT_VAR: &str = "PHASE_RUN_STARTED_AT";

/// Most names a message lists before it says `and N more`.
const MAX_NAMES: usize = 10;

/// HEAD and the tracked files that differ from it, without the `clean_ignore`
/// paths. Two trees are the same when both parts are.
pub(super) struct Tree {
    head: String,
    /// Path and hash of the content; `None` for a file that cannot be read,
    /// such as a deleted one.
    dirty: BTreeMap<String, Option<Vec<u8>>>,
}

impl Tree {
    pub(super) fn read(repo: &Repo, clean_ignore: &[String]) -> Result<Self, PhaseError> {
        let args = ["diff", "--name-only", "--no-renames", "-z", "HEAD"];
        let diff = worktree_ops::git(repo.root(), args).map_err(PhaseError::git_error)?;
        if diff.code != Some(0) {
            return Err(PhaseError::git_error(format!(
                "`git diff` failed: {}",
                diff.message()
            )));
        }
        let dirty = diff
            .stdout
            .split('\0')
            .filter(|path| !path.is_empty() && !is_clean_ignored(path, clean_ignore))
            .map(|path| {
                let content = fs::read(repo.root().join(path)).ok();
                let hash = content.map(|bytes| Sha256::digest(bytes).to_vec());
                (path.to_owned(), hash)
            })
            .collect();
        Ok(Self {
            head: repo.head_sha()?,
            dirty,
        })
    }

    /// The tracked files whose content is not the same as in `earlier`, which
    /// has the same HEAD.
    fn changed_since(&self, earlier: &Self) -> Vec<String> {
        let paths: BTreeSet<&String> = self.dirty.keys().chain(earlier.dirty.keys()).collect();
        paths
            .into_iter()
            .filter(|path| self.dirty.get(*path) != earlier.dirty.get(*path))
            .cloned()
            .collect()
    }
}

/// The failed first run, with everything the second run needs.
pub(super) struct FirstRun<'a> {
    pub(super) repo: &'a Repo,
    pub(super) config: &'a CompiledConfig,
    pub(super) store: &'a StateStore,
    pub(super) state: &'a CycleState,
    pub(super) ctx: &'a Ctx,
    pub(super) cmd: &'a str,
    pub(super) options: &'a RunOptions,
    pub(super) changed_files: Option<&'a ChangedFiles>,
    pub(super) checks: &'a [PendingCheck],
    /// The tree just before `test_cmd` started.
    pub(super) tree: &'a Tree,
    /// When this `phase run test` began (RFC 3339, UTC).
    pub(super) started_at: &'a str,
    /// The steps to run again.
    pub(super) failed: &'a [String],
    /// The steps that an accepted baseline excuses.
    pub(super) excused: &'a [String],
}

impl FirstRun<'_> {
    /// Why a repeat cannot be compared with the first run, if so. The
    /// wait for the seat can be long, so files and cycle may have changed. A
    /// change during the first run counts too: a failed step may have been
    /// fixed before that run ended.
    fn what_changed(&self) -> Option<String> {
        let tree = match Tree::read(self.repo, self.config.clean_ignore()) {
            Ok(tree) => tree,
            Err(err) => return Some(format!("git cannot tell whether files changed ({err})")),
        };
        if tree.head != self.tree.head {
            return Some("HEAD changed since the first run started".to_owned());
        }
        let changed = tree.changed_since(self.tree);
        if !changed.is_empty() {
            return Some(format!(
                "tracked files changed since the first run started: {}",
                some_names(&changed)
            ));
        }
        match load_config_and_state(self.repo, self.store) {
            Ok((config, state)) => {
                let is_same = state.phase == PhaseKind::Test
                    && state.cycle_id == self.state.cycle_id
                    && config.raw == self.config.raw;
                (!is_same).then(|| "the cycle or its accepted phase.toml changed".to_owned())
            }
            Err(err) => Some(format!("the state of the cycle cannot be read ({err})")),
        }
    }

    /// Runs `test_cmd` with the variables of the first run, `PHASE_RERUN_STEPS`
    /// with `rerun`, [`RETRY_ALONE_VAR`] and [`RUN_STARTED_AT_VAR`]. The files
    /// behind the variables are written again, because another run of this
    /// repository may have replaced them during the wait.
    fn run_again(&self, rerun: &[String]) -> Result<RunOutcome, PhaseError> {
        let mut options = self.options.clone();
        if let Some(files) = self.changed_files {
            options = changed_files_options(options, self.store, files)?;
        }
        let run_dir = self.store.phase_dir().join("run");
        // What this run reports as covered is not read: no check counts as
        // covered by a test_cmd that failed at first (DEC-071).
        let (_, options) = CheckReport::create(&run_dir, self.checks, options)?;
        let options = options
            .env("PHASE_RERUN_STEPS", rerun.join(","))
            .env(RETRY_ALONE_VAR, "1")
            .env(RUN_STARTED_AT_VAR, self.started_at);
        runner::run_shell(self.cmd, &options)
    }

    /// What is wrong with the second run beyond the steps that had to run again.
    fn other_failure(&self, exit_code: i32, steps: &[StepResult]) -> Option<String> {
        let failed = steps.failed_names();
        let new: Vec<String> = failed
            .iter()
            .filter(|name| !self.failed.contains(name) && !self.excused.contains(name))
            .cloned()
            .collect();
        if !new.is_empty() {
            return Some(format!(
                "these steps failed only in the second run: {}",
                some_names(&new)
            ));
        }
        (exit_code != 0 && failed.is_empty()).then(|| {
            format!(
                "the second run ended with exit code {exit_code} although it reported no failed step"
            )
        })
    }
}

/// The commands of the repeats, put together.
pub(super) struct SecondRun {
    exit_code: i32,
    duration_ms: u64,
    pub(super) usage: RunUsage,
    steps: Vec<StepResult>,
    /// The files that the commands changed or created.
    pub(super) changed: Vec<String>,
    output_tail: Option<String>,
}

impl SecondRun {
    /// Adds a later repeat: its result of a step, exit code and output count.
    fn add(&mut self, later: Self) {
        self.exit_code = later.exit_code;
        self.duration_ms = self.duration_ms.saturating_add(later.duration_ms);
        self.usage = self.usage.and(later.usage);
        merge_steps(&mut self.steps, later.steps);
        self.changed.extend(later.changed);
        self.output_tail = later.output_tail;
    }
}

/// The result of the repeats, or why there was none.
#[derive(Default)]
pub(super) struct Retry {
    pub(super) passed_only_alone: Vec<String>,
    /// The other steps that had to run again: failed, skipped or not reported.
    failed_twice: Vec<String>,
    /// Why the run fails even when no step failed twice.
    problem: Option<String>,
    pub(super) second: Option<SecondRun>,
    /// Time spent in line for the repeat without neighbours.
    waited_ms: u64,
}

/// Runs the failed steps once more in the seat that the run holds, and those
/// that fail again beside a neighbour once more without one. It never returns
/// an error, so that the first run is always recorded.
pub(super) fn run(first: &FirstRun<'_>, turn: &mut Turn) -> Retry {
    echo_line(first.ctx, &repeat_line(first.failed, ""));
    let mut retry = Retry::default();
    if let Some(why) = first.what_changed() {
        retry.problem = Some(format!("the failed steps did not run again: {why}"));
        return retry;
    }
    repeat(first, &mut retry, first.failed);

    let left = retry.failed_twice.clone();
    if retry.problem.is_some()
        || left.is_empty()
        || turn.is_alone()
        || turn.shared_with().is_empty()
    {
        return retry;
    }
    echo_line(
        first.ctx,
        &repeat_line(&left, ", without other projects beside them"),
    );
    let waited_before = turn.waited_ms;
    let seat = turn.retake_alone(first.ctx, first.repo);
    retry.waited_ms = turn.waited_ms.saturating_sub(waited_before);
    let obstacle = match seat {
        Ok(()) => first.what_changed(),
        Err(err) => Some(err.to_string()),
    };
    match obstacle {
        Some(why) => retry.problem = Some(format!("the failed steps did not run again: {why}")),
        None => repeat(first, &mut retry, &left),
    }
    retry
}

fn repeat_line(steps: &[String], how: &str) -> String {
    let (noun, verb) = if steps.len() == 1 {
        ("step", "runs")
    } else {
        ("steps", "run")
    };
    format!(
        "{} failed {noun} {verb} once more{how}: {}",
        steps.len(),
        some_names(steps)
    )
}

/// Runs `rerun` once and adds what it says to `retry`. A repeat that does not
/// count leaves the lists as they are.
fn repeat(first: &FirstRun<'_>, retry: &mut Retry, rerun: &[String]) {
    let before = first.repo.dirty_paths().unwrap_or_default();
    let outcome = match first.run_again(rerun) {
        Ok(outcome) => outcome,
        Err(err) => {
            retry.problem = Some(format!("the failed steps could not run again: {err}"));
            return;
        }
    };
    let after = first.repo.dirty_paths().unwrap_or_default();
    let steps = steps::parse_steps(&outcome.stdout, &outcome.stderr);

    if let Some(why) = first.what_changed() {
        retry.problem = Some(format!("the second run does not count: {why}"));
    } else {
        let (passed, failed): (Vec<String>, Vec<String>) = rerun
            .iter()
            .cloned()
            .partition(|name| status_of(&steps, name) == Some(StepStatus::Ok));
        retry.passed_only_alone.extend(passed);
        // In the order of the first run.
        retry.passed_only_alone = first
            .failed
            .iter()
            .filter(|name| retry.passed_only_alone.contains(name))
            .cloned()
            .collect();
        retry.failed_twice = failed;
        retry.problem = first.other_failure(outcome.exit_code, &steps);
    }
    let run = SecondRun {
        exit_code: outcome.exit_code,
        duration_ms: outcome.duration_ms,
        usage: RunUsage::of(&outcome),
        steps,
        changed: changed_by_command(&before, &after, first.config.clean_ignore()),
        output_tail: (!outcome.success())
            .then(|| output_tail(&outcome.stdout, &outcome.stderr))
            .flatten(),
    };
    match &mut retry.second {
        Some(second) => second.add(run),
        None => retry.second = Some(run),
    }
}

impl Retry {
    /// True when every failed step passed in the second run.
    pub(super) fn passed(&self) -> bool {
        self.problem.is_none() && self.failed_twice.is_empty()
    }

    /// True when the second run says something about the failed steps.
    pub(super) fn counts(&self) -> bool {
        !(self.passed_only_alone.is_empty() && self.failed_twice.is_empty())
    }

    /// For the state, next to the record of the first run.
    pub(super) fn record(&self) -> Option<RetryRecord> {
        self.second.as_ref().map(|second| RetryRecord {
            passed_only_alone: self.passed_only_alone.clone(),
            duration_ms: second.duration_ms,
        })
    }

    /// The `retry_alone` value of the journal and the report. `duration_ms` is
    /// missing when the second run did not start.
    pub(super) fn to_json(&self) -> Value {
        let mut value = json!({
            "waited_ms": self.waited_ms,
            "failed_twice": self.failed_twice,
            "problem": self.problem,
        });
        if let Some(second) = &self.second {
            value["duration_ms"] = json!(second.duration_ms);
            value["exit_code"] = json!(second.exit_code);
            value["steps"] = json!(second.steps);
            if let Some(tail) = &second.output_tail {
                value["output_tail"] = json!(tail);
            }
        }
        value
    }

    /// `Passed only when alone: a, b (second run: 3.2 s)`.
    pub(super) fn passed_line(&self) -> String {
        let took = self.second.as_ref().map_or(0, |second| second.duration_ms);
        format!(
            "Passed only when alone: {} (second run: {})",
            self.passed_only_alone.join(", "),
            format_duration(took)
        )
    }

    /// The warning of a run that passed because of the second run.
    pub(super) fn warning(&self) -> String {
        format!(
            "warning: these steps failed at first and passed only when alone, so they are sensitive to load: {}",
            self.passed_only_alone.join(", ")
        )
    }

    /// One command per step that passed only alone, which files it as a task.
    pub(super) fn todo_commands(&self) -> Vec<String> {
        self.passed_only_alone
            .iter()
            .map(|step| {
                let title =
                    format!("Test step {step} passes only when alone: make it robust against load");
                format!(
                    "todo add --title {} --type bug --priority P2 --difficulty 3",
                    quote_arg(&title)
                )
            })
            .collect()
    }

    /// What the second run adds to the message of a failed run: both lists,
    /// and what else went wrong.
    pub(super) fn failure_text(&self) -> String {
        let mut parts = Vec::new();
        if self.counts() {
            let failed: Vec<String> = self
                .failed_twice
                .iter()
                .map(|name| self.describe(name))
                .collect();
            parts.push(format!(
                "after a second run: failed twice: {}; passed only when alone: {}",
                names_or_none(&failed),
                names_or_none(&self.passed_only_alone)
            ));
        }
        parts.extend(self.problem.clone());
        parts.join("; ")
    }

    /// The step, and why it counts as failed when it did not fail again.
    fn describe(&self, name: &str) -> String {
        let steps = self.second.as_ref().map_or(&[][..], |second| &second.steps);
        match status_of(steps, name) {
            None => format!("{name} (not reported)"),
            Some(StepStatus::Skipped) => format!("{name} (skipped)"),
            Some(StepStatus::Ok | StepStatus::Failed) => name.to_owned(),
        }
    }
}

fn status_of(steps: &[StepResult], name: &str) -> Option<StepStatus> {
    let step = steps.iter().find(|step| step.name == name)?;
    Some(step.status)
}

fn names_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// The first [`MAX_NAMES`] of `names`, and how many more there are.
fn some_names(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(MAX_NAMES).map(String::as_str).collect();
    let list = shown.join(", ");
    match names.len().saturating_sub(MAX_NAMES) {
        0 => list,
        more => format!("{list} and {more} more"),
    }
}
